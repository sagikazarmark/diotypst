# typst-live

Synchronous incremental Typst previews and source navigation, on native and wasm.
The host owns one `Session` per project and decides when to compile it.
This crate enables only `ide` and `svg` on `typst-embed`. No UI, scheduler,
pack reader or downloader is required. Supply a prepared `ProjectWorld` with
explicit fonts, inputs, date and package bundles.

## One owner, two views

```rust
use typst_live::{Session, PagePoint};
use typst_live::typst_embed::{FontSet, Project, RenderEnvironment};

// Use your application's font bytes. This example uses typst-assets with `fonts`.
let env = RenderEnvironment::builder()
    .font_set(FontSet::from_font_files(typst_assets::fonts()))
    .build()?;
let mut session = Session::new(env.world(Project::from_source("First draft"))?);
let report = session.compile();
assert_eq!(report.errors, 0);

let left = session.snapshot();
let right = left.clone(); // same pages and diagnostics
let generation = right.layout_generation.unwrap();
let layout = session.layout(generation).unwrap();
let point = layout.positions_for_cursor("main.typ", 1)[0];
let hit = layout.jump_from_click(PagePoint { y: point.y - 2.0, ..point });
assert!(hit.is_some());

session.edit("main.typ", 6..11, "edition")?;
assert!(session.layout(generation).is_none());
assert!(session.snapshot().is_stale());
session.compile();
let next = session.snapshot(); // distribute to both views
assert_ne!(left.layout_generation, next.layout_generation);
# Ok::<(), Box<dyn std::error::Error>>(())
```

Keep the owner outside either viewer. Send edits and clicks back to that owner.
Pass the **displayed** `layout_generation` with each query, even when two
snapshots look identical. `Session::layout` rejects another session's token,
uncompiled edits, failed attempts and older generations. A `Layout` borrows
the session, so it cannot outlive an edit. `Layout::source` returns the exact
incremental source; reparsing the same text can assign different spans.

## State and reuse

- `Snapshot::revision` counts requested input changes. `report` describes the
  latest completed attempt, with its input revision, distinct generation, timings
  and counts. Before the first attempt it is `None`. `is_dirty()` means a compile
  is needed. A failure updates diagnostics and `missing_packages` but retains the
  last good images; `is_stale()` distinguishes those from an initial failure.
- `set_file` accepts text or binary data. `edit` uses half-open UTF-8 byte ranges.
  `replace_project`, `replace_environment` and `replace_package_overrides` keep
  the incremental world. The owner supplies missing resources and recompiles.
  Compiler warnings are nonfatal; missing glyphs are checked in the final frames.
- Each `RenderedPage` is a distinct zero-based `index` within a snapshot. Use
  the index for a view slot and `image_hash` for image reuse, never as a unique
  occurrence key. `image` shares a `SvgPage` with raw `svg`, `width_pt` and
  `height_pt`; display it as an image. Only the last
  successful set is cached. `set_svg_options` affects both output and reuse.
  Page points are relative to the image, including any bleed.
- `Jump::Source` includes the source (check its file ID for package origin) and
  a byte offset. `Jump::Text` returns a generated run without a source span.
  `Jump::Url` and `Jump::Page` leave link handling to the host.
- For geometry, pair `layout.document().pages()` with `layout.pages()` in order.
  Cache span-based geometry by `frame_hash` and resolve offsets for each generation
  using `layout.world()`. For PDF, enable `pdf` on `typst-embed` and call
  `export_pdf(layout.world(), layout.document(), &options)` through the same
  checked borrow. HTML needs its own compilation.
