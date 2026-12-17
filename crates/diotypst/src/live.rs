use crate::component::base64_encode;
use dioxus::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;
use typst_session::{Driver, DriverState, Generation, PagePoint, Session};

/// Initialize one project owner on mount. Compile synchronously for first
/// paint (including SSR) unless `init` already compiled this revision.
///
/// Pass clones to child components and submit edits through [`Driver::update`].
/// For an existing driver, including [`Driver::with_packages`], skip this
/// hook and attach directly with [`use_live_preview`].
pub fn use_live_session(init: impl FnOnce() -> Session) -> Driver {
    use_hook(|| {
        let mut session = init();
        if session.snapshot().is_dirty() {
            session.compile();
        }
        Driver::new(session)
    })
}

/// Subscribe to a caller-owned driver, reading its latest state synchronously.
/// Swapping drivers replaces the subscription and displayed state together.
/// Unmounting releases this view, never shutting down other owners.
///
/// Attach independently or share the returned signal among views to share
/// the encoded image cache too. A dirty external driver stays asynchronous:
/// compile its session before handing it to the driver for synchronous SSR.
pub fn use_live_preview(driver: &Driver) -> ReadSignal<LivePreview> {
    let mut attached = use_hook(|| CopyValue::new(driver.clone()));
    let mut preview = use_signal(|| LivePreview::new(driver.state(), &[]));
    let mut subscription = use_future(move || async move {
        let mut updates = attached.peek().subscribe();
        while let Some(state) = updates.next().await {
            if preview.peek().state != state {
                let next = LivePreview::new(state, &preview.peek().pages);
                preview.set(next);
            }
        }
        // Explicit shutdown ends delivery. Retain the images without a query token.
        let last = LivePreview::new(attached.peek().state(), &preview.peek().pages);
        preview.set(last);
    });
    if *attached.peek() != *driver {
        attached.set(driver.clone());
        subscription.restart();
        preview.set(LivePreview::new(driver.state(), &[]));
    }
    preview.into()
}

/// One publication, including package progress, diagnostics and the pages
/// to display. Use `state.current_generation()` for queries, even if a stale
/// page is still visible.
#[derive(Clone, PartialEq)]
pub struct LivePreview {
    pub state: DriverState,
    pub pages: Arc<[PreviewPage]>,
}

impl LivePreview {
    fn new(state: DriverState, previous: &[PreviewPage]) -> Self {
        // Keep only the last displayed set. An image may move or occur twice;
        // neither its position nor its source generation belongs in this key.
        let mut images: HashMap<_, _> = previous
            .iter()
            .map(|page| (page.image_hash, page.src.clone()))
            .collect();
        let pages = state
            .snapshot
            .pages
            .iter()
            .map(|page| {
                let src = images.entry(page.image_hash).or_insert_with(|| {
                    let data = base64_encode(page.image.svg.as_bytes());
                    ImageUrl(format!("data:image/svg+xml;base64,{data}").into())
                });
                PreviewPage {
                    index: page.index,
                    width_pt: page.image.width_pt,
                    height_pt: page.image.height_pt,
                    generation: state.current_generation(),
                    image_hash: page.image_hash,
                    src: src.clone(),
                }
            })
            .collect();
        Self { state, pages }
    }
}

#[derive(Clone)]
struct ImageUrl(Arc<str>);

impl PartialEq for ImageUrl {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// One occurrence, keyed in RSX by `index`, never by image content.
#[derive(Clone, PartialEq)]
pub struct PreviewPage {
    /// Zero-based index in this layout.
    pub index: usize,
    pub width_pt: f64,
    pub height_pt: f64,
    /// Absent while stale, busy or closed.
    pub generation: Option<Generation>,
    image_hash: u128,
    src: ImageUrl,
}

impl PreviewPage {
    /// Cached SVG data URL for use as an image source.
    pub fn src(&self) -> &str {
        &self.src.0
    }

    /// Convert image-relative CSS pixels to points (including rendered bleed).
    /// Reject hidden images, invalid measurements and clicks outside the image.
    pub fn point_at(&self, x: f64, y: f64, width: f64, height: f64) -> Option<PagePoint> {
        if ![width, height, self.width_pt, self.height_pt]
            .iter()
            .all(|v| v.is_finite() && *v > 0.0)
            || !(0.0..=width).contains(&x)
            || !(0.0..=height).contains(&y)
        {
            return None;
        }
        Some(PagePoint {
            page: self.index,
            x: x / width * self.width_pt,
            y: y / height * self.height_pt,
        })
    }

    /// Absolute overlay position and optional dimensions in image points.
    /// Omit a dimension for a CSS-sized marker or fixed-width caret. Percentages
    /// track the image through resizes without observing the DOM.
    pub fn overlay_style(&self, x: f64, y: f64, width: Option<f64>, height: Option<f64>) -> String {
        let mut style = String::from("position:absolute;");
        for (property, value, extent) in [
            ("left", Some(x), self.width_pt),
            ("top", Some(y), self.height_pt),
            ("width", width, self.width_pt),
            ("height", height, self.height_pt),
        ] {
            if let Some(value) = value {
                if extent <= 0.0 || !value.is_finite() {
                    return "display:none".into();
                }
                style.push_str(&format!("{property}:{}%;", 100.0 * value / extent));
            }
        }
        style
    }
}

/// Display policy for one page. No viewer-global state or toolbar.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
pub enum PageZoom {
    #[default]
    FitWidth,
    /// Fit both axes of a viewport with `container-type: size`.
    FitPage,
    /// 1.0 is 100% (96 CSS pixels per 72 points).
    Scale(f64),
}

impl PageZoom {
    /// Fixed zoom for a measured pane, e.g. to align several pages and a ruler
    /// to the first page. `available_px` excludes padding and scrollbars.
    pub fn fit_width(available_px: f64, width_pt: f64) -> Self {
        let scale = available_px / width_pt * 72.0 / 96.0;
        if scale.is_finite() && scale > 0.0 {
            Self::Scale(scale)
        } else {
            Self::FitWidth
        }
    }

    fn width(self, page: &PreviewPage) -> String {
        match self {
            Self::Scale(scale) if scale.is_finite() && scale > 0.0 => {
                format!("{}px", page.width_pt * scale * 96.0 / 72.0)
            }
            Self::FitPage if page.height_pt > 0.0 => {
                format!("min(100%, {}cqh)", 100.0 * page.width_pt / page.height_pt)
            }
            _ => "100%".into(),
        }
    }
}

/// A click on a current page. Pass `generation` to [`Driver::query`] and
/// discard a rejected result; never substitute a newer token.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PageClick {
    pub generation: Generation,
    pub point: PagePoint,
    pub modifiers: Modifiers,
}

/// A positioned image with arbitrary overlay children. Use
/// [`PreviewPage::overlay_style`] and `pointer-events:none` for passive overlays.
/// Clicks on interactive children are separate from image clicks. Global
/// attributes apply to the positioned wrapper. Use `onmousedown` to control
/// focus synchronously before the image click (e.g. `event.prevent_default()`).
#[component]
pub fn LivePage(
    page: PreviewPage,
    #[props(default)] zoom: PageZoom,
    onclick: Option<EventHandler<PageClick>>,
    onmousedown: Option<EventHandler<MouseEvent>>,
    #[props(extends = GlobalAttributes)] attributes: Vec<Attribute>,
    #[props(default = rsx! {})] children: Element,
) -> Element {
    let width = zoom.width(&page);
    let clicked = page.clone();
    let mut mounted = use_hook(|| CopyValue::new(None));
    rsx! {
        div {
            "data-page": "{page.index}",
            style: "position:relative; flex:none; width:{width}; aspect-ratio:{page.width_pt} / {page.height_pt};",
            ..attributes,
            SvgImage {
                src: page.src.clone(),
                index: page.index,
                onmousedown,
                onmounted: move |event: MountedEvent| mounted.set(Some(event.data())),
                onclick: move |event: MouseEvent| {
                    let (Some(handler), Some(generation), Some(image)) =
                        (onclick, clicked.generation, mounted.peek().clone()) else { return };
                    let page = clicked.clone();
                    let position = event.client_coordinates();
                    let modifiers = event.modifiers();
                    spawn(async move {
                        if let Ok(rect) = image.get_client_rect().await
                            && let Some(point) = page.point_at(
                                position.x - rect.origin.x, position.y - rect.origin.y,
                                rect.size.width, rect.size.height,
                            )
                        {
                            handler.call(PageClick { generation, point, modifiers });
                        }
                    });
                },
            }
            {children}
        }
    }
}

// Keep the large src attribute out of overlay, zoom and generation updates.
#[component]
fn SvgImage(
    src: ImageUrl,
    index: usize,
    onmousedown: Option<EventHandler<MouseEvent>>,
    onmounted: EventHandler<MountedEvent>,
    onclick: EventHandler<MouseEvent>,
) -> Element {
    rsx! {
        img {
            src: "{src.0}", alt: "Page {index + 1}", draggable: false,
            style: "display:block; width:100%; height:100%; user-select:none;",
            onmounted: move |event| onmounted.call(event),
            onmousedown: move |event| {
                if let Some(handler) = onmousedown {
                    handler.call(event);
                }
            },
            onclick: move |event| onclick.call(event),
        }
    }
}
