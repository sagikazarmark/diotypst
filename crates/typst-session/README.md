# typst-session

Incremental Typst previews and source navigation, on native and wasm.
Own one `Session` per project or give it to the optional `Driver`.
The library enables only `ide` and `svg` on `typst-embed`. No UI, scheduler,
pack reader or downloader is required. Supply a prepared `ProjectWorld` with
explicit fonts, inputs, date and package bundles.

## One owner, two views

This example uses Typst's standard fonts. Omit `typst-assets` if you supply
your own font bytes.

```toml
[dependencies]
typst-session = "0.3"
typst-assets = { version = "=0.15.1", features = ["fonts"] }
```

```rust
use typst_session::{Session, PagePoint};
use typst_session::typst_embed::{FontSet, Project, RenderEnvironment};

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

## Scheduled previews (`driver` feature)

Enable `features = ["driver"]` on `typst-session` (Rust 1.92+,
Typst 0.15.1). No async runtime is required. Native builds use one session
thread. On `wasm32-unknown-unknown` the driver batches edits across browser input
events. It schedules compilation after 8 ms without an edit or 100 ms from the
start of the batch, whichever comes first. FIFO reads still run during the wait.
Browser timers can run late; compilation runs inline on the main thread.

```rust
# #[cfg(all(feature = "driver", not(target_arch = "wasm32")))]
# pollster::block_on(async {
use typst_session::{Driver, Session};
# use typst_session::typst_embed::{FontSet, Project, RenderEnvironment};
# let environment = RenderEnvironment::builder()
#     .font_set(FontSet::from_font_files(typst_assets::fonts())).build().unwrap();
# let project = Project::from_source("Draft");
let driver = Driver::new(Session::new(environment.world(project)?));
let mut view = driver.subscribe();
driver.update(|s| s.edit("main.typ", 0..0, "Hello ").unwrap())?;

while let Some(state) = view.next().await {
    // Display state.snapshot.pages, including stale pages during edits.
    if state.is_busy() { continue; }
    if let Some(token) = state.current_generation() {
        let points = driver.query(token, |layout| {
            layout.positions_for_cursor("main.typ", 1)
        }).await;
        // None means superseded or shut down.
        if let Some(points) = points { println!("{points:?}"); }
    }
    break;
}
# Ok::<(), Box<dyn std::error::Error>>(())
# }).unwrap();
```

Keep a handle at the project owner. Clone it for editing, and call `subscribe`
per viewer. Each subscription sees the current state and then only the latest
change; a slow viewer never queues old page sets. A precompiled session is
available immediately. Dropping a subscription does not stop work. Dropping
the last handle or calling `shutdown()` stops the driver and cancels pending
resolution. Synchronous work already running can finish; shutdown does not join it.

- `update` accepts a `Send + 'static` callback for input changes. Submit every
  edit in order; the driver drains queued changes before compiling. `Ok(())`
  means queued, not that the edit validated. Handle edit errors in the callback.
  Use `read` for FIFO input reads (e.g. cloning the project for saving).
- `requested` counts queued changes including retries. `pending` is set at
  submission, before the owner can apply them. Subscribers are notified once
  when a batch becomes pending. `driver.state().requested` reflects further
  submissions immediately. The enclosed `snapshot` describes the last publication.
  Use **`DriverState::is_stale()`** for display
  and **`current_generation()`** from the displayed state for interactions.
  `query` checks the token before dispatch, on the owner and at answer delivery.
  Return owned results; recheck the token after any further asynchronous work.
- `is_busy()` includes fetching. An idle failure still has diagnostics and may
  have stale images. Inspect `snapshot.missing_packages` even without a source.

### Package ownership

`Driver::new` acquires nothing. For live acquisition, use
`Driver::with_packages(session, Arc::new(source))` with a `PackageSource`,
for example `MemoryPackages` or a policy-gated source from `typst-package-source`.
Enable `browser` on that crate for `FetchPackageSource` on wasm, or `download`
for a native `SyncPackageSourceChain::universe(downloader)`. Native resolution
runs on separate threads with `pollster`; browser futures run as local tasks.
Use a closed world and one acquisition owner. For separate batch work use
`typst_embed::prepare_packages` with its synchronous preflight compiles.

Outstanding imports appear in `fetching`. Failures in `failures` are separate
from Typst's located diagnostics. They stay cached by exact spec across edits;
call `retry_package(spec)` to retry a still-missing import. Successful responses
enrich the base environment and trigger another compile to discover transitive
imports. `resolved` contains the acquired bundles for persistence. Preserve them
when changing inputs via `s.world().environment().to_builder()`; replacing the
entire environment replaces its packages too. Explicit overrides take precedence.
A removed import or manual replacement cancels an outstanding request; obsolete
responses cannot overwrite current contents.
