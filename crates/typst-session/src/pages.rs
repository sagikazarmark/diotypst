use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use typst::World;
use typst::diag::SourceDiagnostic;
use typst::layout::{Frame, FrameItem};
use typst::syntax::Span;
use typst::text::is_default_ignorable;
use typst::utils::hash128;
use typst_embed::{
    PagedDocument, RenderDiagnostic, SvgOptions, SvgPage, export_svg_page_with_options,
    to_render_diagnostics,
};

/// One occurrence in document order. Only the SVG is interchangeable between
/// visually identical pages; the source spans can differ.
#[derive(Clone, Debug)]
pub struct RenderedPage {
    /// Zero-based index within this snapshot, not an image identifier.
    pub index: usize,
    /// Span-sensitive cache key. Resolve spans anew on each generation.
    pub frame_hash: u128,
    /// SVG cache key, including rendering options. May repeat within a document.
    pub image_hash: u128,
    /// Complete SVG image, without a data URL or a browser-specific wrapper.
    pub image: Arc<SvgPage>,
    /// Position of the frame origin within the image (zero without rendered bleed).
    pub origin_x_pt: f64,
    pub origin_y_pt: f64,
    missing: Arc<[(char, Span)]>,
}

impl PartialEq for RenderedPage {
    fn eq(&self, other: &Self) -> bool {
        self.index == other.index
            && self.frame_hash == other.frame_hash
            && Arc::ptr_eq(&self.image, &other.image)
    }
}

pub(super) fn render(
    document: &PagedDocument,
    options: &SvgOptions,
    previous: &[RenderedPage],
) -> (Arc<[RenderedPage]>, usize) {
    // Both indexes die with this pass. Only the last good pages are retained.
    let frames: HashMap<_, _> = previous.iter().map(|p| (p.frame_hash, p)).collect();
    let mut images: HashMap<_, _> = previous
        .iter()
        .map(|p| (p.image_hash, p.image.clone()))
        .collect();
    let mut rendered = 0;
    let pages = document
        .pages()
        .iter()
        .enumerate()
        .map(|(index, page)| {
            // Logical page number, supplement and numbering don't enter SVG export.
            // If a number is printed, its glyphs are already in the frame.
            let settings = (&page.fill, page.bleed, options);
            let frame_hash = hash128(&(&page.frame, settings));
            if let Some(&old) = frames.get(&frame_hash) {
                return RenderedPage {
                    index,
                    ..old.clone()
                };
            }

            // A reparse or insertion may change every span on an otherwise identical
            // page. Normalize only on a fast-path miss; never modify the real layout.
            let mut visual = page.frame.clone();
            let mut missing = Vec::new();
            strip_sources(&mut visual, &mut missing);
            let image_hash = hash128(&(visual, settings));
            let image = images.entry(image_hash).or_insert_with(|| {
                rendered += 1;
                Arc::new(export_svg_page_with_options(page, options))
            });
            let bleed = if options.render_bleed {
                page.bleed
            } else {
                Default::default()
            };
            RenderedPage {
                index,
                frame_hash,
                image_hash,
                image: image.clone(),
                origin_x_pt: bleed.left.to_pt(),
                origin_y_pt: bleed.top.to_pt(),
                missing: missing.into(),
            }
        })
        .collect();
    (pages, rendered)
}

// typst-svg ignores tags and source locations. Keep transforms, labels, links,
// clipping, paints, font instances, glyph placement and all other drawing data.
fn strip_sources(frame: &mut Frame, missing: &mut Vec<(char, Span)>) {
    frame.retain(|item| {
        match item {
            FrameItem::Group(group) => {
                group.parent = None;
                strip_sources(&mut group.frame, missing);
            }
            FrameItem::Text(text) => {
                for glyph in &mut text.glyphs {
                    if glyph.id == 0
                        && let Some(cluster) = text.text.get(glyph.range())
                    {
                        for c in cluster.chars() {
                            if !c.is_whitespace() && !c.is_control() && !is_default_ignorable(c) {
                                missing.push((c, glyph.span.0));
                            }
                        }
                    }
                    glyph.span = (Span::detached(), 0);
                }
            }
            FrameItem::Image(_, _, span) | FrameItem::Shape(_, span) => *span = Span::detached(),
            FrameItem::Link(..) => {}
            FrameItem::Tag(_) => return false,
        }
        true
    });
}

pub(super) fn glyph_warnings(
    world: &dyn World,
    pages: &[RenderedPage],
    diagnostics: &mut Vec<RenderDiagnostic>,
) -> Vec<char> {
    let mut seen = HashSet::new();
    let mut missing = Vec::new();
    let mut warnings = Vec::new();
    for &(c, span) in pages.iter().flat_map(|p| p.missing.iter()) {
        // Ignore supported characters in clusters and deliberately disabled fallback.
        if seen.insert(c)
            && world
                .book()
                .select_fallback(None, Default::default(), c.encode_utf8(&mut [0; 4]))
                .is_none()
        {
            missing.push(c);
            let message = format!("missing glyph for “{c}” (U+{:04X})", c as u32);
            warnings.push(
                SourceDiagnostic::warning(span, message)
                    .with_hint("add a local font that supports this character"),
            );
        }
    }
    diagnostics.extend(to_render_diagnostics(world, warnings));
    missing
}
