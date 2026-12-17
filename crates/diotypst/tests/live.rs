#![cfg(feature = "live")]

use diotypst::typst_session::{Driver, Session};
use diotypst::{
    FontSet, LivePage, LivePreview, PageZoom, Project, RenderEnvironment, use_live_preview,
    use_live_session,
};
use dioxus::prelude::*;
use std::cell::OnceCell;
use std::rc::Rc;
use std::time::Duration;

const REPEATED: &str = "#set page(width: 144pt, height: 72pt, margin: 10pt)
Same
#pagebreak()
Same";

fn session(source: &str) -> Session {
    let environment = RenderEnvironment::builder()
        .font_set(FontSet::from_font_files(typst_assets::fonts()))
        .build()
        .unwrap();
    Session::new(environment.world(Project::from_source(source)).unwrap())
}

#[component]
fn Owner() -> Element {
    let driver = use_live_session(|| session(REPEATED));
    rsx! {
        Viewer { driver: driver.clone(), zoom: PageZoom::FitWidth }
        Viewer { driver, zoom: PageZoom::Scale(1.5) }
    }
}

#[component]
fn Viewer(driver: Driver, zoom: PageZoom) -> Element {
    let preview = use_live_preview(&driver);
    let view = preview.read();
    assert_eq!(view.state.current_generation().unwrap().number(), 1);
    assert_eq!(view.state.snapshot.report.unwrap().pages_rendered, 1);
    rsx! {
        for page in view.pages.iter() {
            LivePage { key: "{page.index}", page: page.clone(), zoom,
                class: "sheet", tabindex: "-1",
                onmousedown: move |event: MouseEvent| event.prevent_default(),
                span { style: page.overlay_style(36.0, 36.0, None, Some(18.0)), "Marker" }
            }
        }
    }
}

#[test]
fn ssr_has_both_viewers_and_overlays_before_polling() {
    let html = dioxus_ssr::render_element(rsx! { Owner {} });
    assert_eq!(html.matches("data:image/svg+xml;base64,").count(), 4);
    assert!(!html.contains("<svg"));
    assert_eq!(html.matches("alt=\"Page 2\"").count(), 2);
    assert_eq!(html.matches("class=\"sheet\"").count(), 4);
    assert_eq!(html.matches("width:288px").count(), 2);
    assert_eq!(html.matches("left:25%;top:50%;height:25%").count(), 4);
}

type Handles = Rc<OnceCell<(Signal<Driver>, ReadSignal<LivePreview>)>>;

fn mount(driver: &Driver) -> (VirtualDom, Signal<Driver>, ReadSignal<LivePreview>) {
    fn app((driver, handles): (Driver, Handles)) -> Element {
        let owner = use_signal(|| driver);
        let preview = use_live_preview(&owner.read());
        handles.get_or_init(|| (owner, preview));
        let view = preview.read();
        rsx! {
            for page in view.pages.iter() {
                LivePage { key: "{page.index}", page: page.clone() }
            }
        }
    }
    let handles = Handles::default();
    let mut dom = VirtualDom::new_with_props(app, (driver.clone(), handles.clone()));
    dom.rebuild_in_place();
    let (owner, preview) = *handles.get().unwrap();
    (dom, owner, preview)
}

async fn drive(dom: &mut VirtualDom, done: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            dom.wait_for_work().await;
            dom.render_immediate(&mut dioxus::dioxus_core::NoOpMutations);
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn attached_views_survive_edits_remount_and_driver_replacement() {
    let mut initial = session(REPEATED);
    initial.compile();
    let driver = Driver::new(initial);
    let (mut dom, mut owner, preview) = mount(&driver);
    let (other, _, second) = mount(&driver);
    let first = preview.peek().pages[0].clone();
    let repeated = second.peek().pages[1].clone();
    assert_eq!(first.generation, repeated.generation);
    assert!(std::ptr::eq(first.src(), preview.peek().pages[1].src()));
    let point = repeated.point_at(80.0, 80.0, 320.0, 160.0).unwrap();
    assert_eq!((point.page, point.x, point.y), (1, 36.0, 36.0));
    assert!(first.point_at(0.0, 0.0, 0.0, 0.0).is_none());
    assert!(first.point_at(101.0, 0.0, 100.0, 50.0).is_none());
    assert_eq!(
        PageZoom::fit_width(288.0, first.width_pt),
        PageZoom::Scale(1.5)
    );
    drop(other);

    driver
        .update(|s| s.set_file("main.typ", "#let broken =").unwrap())
        .unwrap();
    drive(&mut dom, || {
        let view = preview.peek();
        view.state.is_stale() && !view.state.is_busy()
    })
    .await;
    assert!(preview.peek().pages[0].generation.is_none());
    assert!(std::ptr::eq(first.src(), preview.peek().pages[0].src()));

    driver
        .update(|s| {
            let inserted = REPEATED.replacen("Same", "New\n#pagebreak()\nSame", 1);
            s.set_file("main.typ", inserted).unwrap();
        })
        .unwrap();
    drive(&mut dom, || preview.peek().pages.len() == 3).await;
    assert!(std::ptr::eq(first.src(), preview.peek().pages[2].src()));
    assert_ne!(first.generation, preview.peek().pages[2].generation);
    let (remounted, _, second) = mount(&driver);
    assert_eq!(
        second.peek().pages[2].generation,
        preview.peek().pages[2].generation
    );
    drop(remounted);

    let mut replacement = session("Independent");
    replacement.compile();
    let next = Driver::new(replacement);
    owner.set(next.clone());
    drive(&mut dom, || preview.peek().pages.len() == 1).await;
    assert_eq!(
        preview.peek().pages[0].generation,
        next.state().current_generation()
    );
    assert_ne!(preview.peek().pages[0].generation, first.generation);
    driver.shutdown();
    next.update(|s| s.set_file("main.typ", REPEATED).unwrap())
        .unwrap();
    drive(&mut dom, || preview.peek().pages.len() == 2).await;
    next.shutdown();
    drive(&mut dom, || preview.peek().pages[0].generation.is_none()).await;
}
