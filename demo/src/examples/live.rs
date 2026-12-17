use diotypst::typst_session::{Driver, Jump, Session};
use diotypst::{
    DownloadFile, LivePage, PageClick, PageZoom, Project, trigger_browser_download,
    use_live_preview, use_live_session, use_typst_defaults,
};
use dioxus::prelude::*;

const SOURCE: &str = "#set page(width: 240pt, height: 96pt, margin: 20pt)
= Shared pages
#pagebreak()
= Shared pages";

#[component]
pub fn LiveExample() -> Element {
    let defaults = use_typst_defaults();
    let driver = use_live_session(|| {
        let project = Project::from_source(SOURCE);
        Session::new(defaults.environment().world(project).unwrap())
    });
    let mut second = use_signal(|| true);
    let edits = driver.clone();
    rsx! {
        textarea {
            class: "textarea w-full font-mono", rows: 5, "aria-label": "Live page source",
            initial_value: SOURCE,
            oninput: move |event| {
                let source = event.value();
                edits.update(move |s| s.set_file("main.typ", source).unwrap()).unwrap();
            },
        }
        button { class: "btn btn-sm my-3", onclick: move |_| second.toggle(),
            if second() { "Hide second view" } else { "Show second view" }
        }
        div { class: "grid gap-5 md:grid-cols-2",
            Viewer { driver: driver.clone() }
            if second() { Viewer { driver } }
        }
    }
}

#[component]
fn Viewer(driver: Driver) -> Element {
    let preview = use_live_preview(&driver);
    let view = preview.read();
    let generation = view.state.current_generation();
    let mut zoom = use_signal(|| PageZoom::FitWidth);
    let mut marker = use_signal(|| None::<(PageClick, usize)>);
    let mut error = use_signal(String::new);
    let navigate = driver.clone();
    let click = use_callback(move |click: PageClick| {
        let driver = navigate.clone();
        spawn(async move {
            if let Some(hit) = driver
                .query(click.generation, move |layout| {
                    layout.jump_from_click(click.point)
                })
                .await
            {
                marker.set(match hit {
                    Some(Jump::Source { offset, .. }) => Some((click, offset)),
                    _ => None,
                });
            }
        });
    });
    let selected = marker().filter(|(click, _)| Some(click.generation) == generation);
    rsx! {
        section { class: "min-w-0",
            div { class: "flex flex-wrap gap-2",
                button { class: "btn btn-xs", onclick: move |_| zoom.set(PageZoom::FitWidth), "Fit width" }
                button { class: "btn btn-xs", onclick: move |_| zoom.set(PageZoom::Scale(1.5)), "150%" }
                button {
                    class: "btn btn-xs", disabled: generation.is_none(),
                    onclick: move |_| {
                        let Some(token) = generation else { return };
                        let driver = driver.clone();
                        spawn(async move {
                            let Some(file) = driver.query(token, |layout| {
                                let pages: Vec<_> = layout.pages().iter().map(|p| p.image.svg.as_bytes()).collect();
                                DownloadFile::from_pages("preview", "svg", "image/svg+xml", &pages)
                            }).await else { return };
                            match file.map_err(|e| e.to_string()).and_then(|file| {
                                trigger_browser_download(&file).map_err(|e| e.to_string())
                            }) {
                                Ok(()) => error.set(String::new()),
                                Err(message) => error.set(message),
                            }
                        });
                    },
                    "Save SVG"
                }
            }
            p { class: "my-2 text-sm", role: "status",
                if view.state.is_busy() { "Rendering…" }
                else if view.state.is_stale() { "Out of date" }
                else if let Some(token) = generation { "Layout {token.number()}" }
                if let Some((hit, offset)) = selected { " · Page {hit.point.page + 1}, byte {offset}" }
                " {error}"
            }
            for diagnostic in view.state.snapshot.diagnostics.iter() {
                p { class: "text-sm", "{diagnostic.message()}" }
            }
            div { class: "space-y-3 overflow-auto",
                for page in view.pages.iter() {
                    LivePage {
                        key: "{page.index}", page: page.clone(), zoom: zoom(),
                        class: "bg-white", onclick: move |event| click.call(event),
                        if let Some((hit, _)) = selected.filter(|(hit, _)| hit.point.page == page.index) {
                            span {
                                class: "pointer-events-none size-3 -translate-1/2 rounded-full bg-primary/60",
                                style: page.overlay_style(hit.point.x, hit.point.y, None, None),
                            }
                        }
                    }
                }
            }
        }
    }
}
