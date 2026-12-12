use crate::{RenderDiagnostic, to_render_diagnostics};
use typst::World;
use typst::foundations::Output;
#[cfg(feature = "html")]
use typst_html::HtmlDocument;
use typst_layout::PagedDocument;

/// A successful compilation, before applying application policy or exporting.
/// Keep the corresponding world at the same revision for span lookups.
#[derive(Clone, Debug)]
pub struct Compilation<D> {
    /// The finished document, reusable by exporters for this target.
    pub document: D,
    /// All compiler warnings, including unknown font families.
    pub warnings: Vec<RenderDiagnostic>,
}

/// Compile a paged document without requiring an export feature.
///
/// On failure, returns errors followed by warnings. On success, check
/// [`RenderDiagnostic::missing_font`] in the warnings to reject fallback fonts.
pub fn compile_paged(
    world: &dyn World,
) -> Result<Compilation<PagedDocument>, Vec<RenderDiagnostic>> {
    compile(world)
}

/// Compile a semantic HTML document with the same diagnostic policy as
/// [`compile_paged`]. The world must enable Typst's HTML feature, e.g. via
/// [`crate::ProjectWorld::for_html`].
#[cfg(feature = "html")]
pub fn compile_html(world: &dyn World) -> Result<Compilation<HtmlDocument>, Vec<RenderDiagnostic>> {
    compile(world)
}

fn compile<D: Output>(world: &dyn World) -> Result<Compilation<D>, Vec<RenderDiagnostic>> {
    let warned = typst::compile::<D>(world);
    match warned.output {
        Ok(document) => Ok(Compilation {
            document,
            warnings: to_render_diagnostics(world, warned.warnings),
        }),
        Err(errors) => Err(to_render_diagnostics(
            world,
            errors.into_iter().chain(warned.warnings),
        )),
    }
}
