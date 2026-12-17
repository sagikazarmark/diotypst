use std::sync::Arc;
use typst::layout::{Abs, Frame, FrameItem, Point};
use typst_embed::{
    DiagnosticSeverity, FontSet, PackageBundle, PackageBundleSet, Project, RenderDate,
    RenderEnvironment, export_svg,
};
use typst_session::{Jump, Layout, PagePoint, Session, SvgOptions};

const MAIN: &str = "main.typ";
const DOC: &str = "#set page(width: 10cm, height: 6cm, margin: 1cm)\n= Title\n\nHello *world*, this is a test.\n\n#pagebreak()\nSecond page text.\n";

fn session(text: &str) -> Session {
    let env = RenderEnvironment::builder()
        .font_set(FontSet::from_font_files(typst_assets::fonts()))
        .render_date(RenderDate::from_ymd(2026, 12, 6).unwrap())
        .input("name", "Ada")
        .build()
        .unwrap();
    Session::new(env.world(Project::from_source(text)).unwrap())
}

fn current(s: &Session) -> Layout<'_> {
    s.layout(s.snapshot().layout_generation.unwrap()).unwrap()
}

fn click_at(layout: Layout<'_>, path: &str, offset: usize) -> Jump {
    let p = layout.positions_for_cursor(path, offset)[0];
    layout
        .jump_from_click(PagePoint {
            x: p.x + 0.5,
            y: p.y - 2.0,
            ..p
        })
        .unwrap()
}

#[test]
fn dirty_failure_and_recovery_only_allow_the_exact_current_layout() {
    let mut s = session(DOC);
    assert!(s.snapshot().is_dirty());
    assert!(!s.snapshot().is_stale());
    let first = s.compile();
    assert_eq!((first.pages, first.pages_rendered), (2, 2));
    let view = s.snapshot();
    let other_view = view.clone();
    assert!(Arc::ptr_eq(&view.pages, &other_view.pages));
    assert!(view.pages[0].image.svg.starts_with("<svg"));
    assert!((view.pages[0].image.width_pt - 283.46).abs() < 0.1);
    let mut independent = session(DOC);
    assert!(s.layout(independent.compile().generation).is_none());
    let typo = "#unknown-function()\n";
    s.edit(MAIN, DOC.len()..DOC.len(), typo).unwrap();
    assert!(s.snapshot().is_stale() && s.snapshot().is_dirty());
    assert!(s.layout(first.generation).is_none());
    let failed = s.compile();
    let stale = s.snapshot();
    assert_eq!((failed.errors, failed.pages_rendered), (1, 0));
    assert_eq!(stale.report, Some(failed));
    assert!(stale.is_stale() && !stale.is_dirty());
    assert_eq!(stale.layout_generation, Some(first.generation));
    assert!(Arc::ptr_eq(&stale.pages, &view.pages));
    assert_eq!(stale.diagnostics[0].severity(), DiagnosticSeverity::Error);
    assert_eq!(stale.diagnostics[0].source_range().unwrap().start_line(), 7);
    assert!(s.layout(first.generation).is_none() && s.layout(failed.generation).is_none());

    s.edit(MAIN, DOC.len()..DOC.len() + typo.len(), "").unwrap();
    let at = DOC.find("Second").unwrap();
    s.edit(MAIN, at..at, "The ").unwrap();
    let good = s.compile();
    assert_eq!((good.errors, good.pages_rendered), (0, 1));
    assert_eq!(good.revision, failed.revision + 2);
    let recovered = s.snapshot();
    assert!(!recovered.is_stale() && !recovered.is_dirty());
    assert!(recovered.diagnostics.is_empty());
    assert!(Arc::ptr_eq(&recovered.pages[0].image, &view.pages[0].image));
    assert_ne!(recovered.pages[1].image, view.pages[1].image);
    let layout = s.layout(good.generation).unwrap();
    assert_eq!(
        layout.source(MAIN).unwrap().text(),
        DOC.replace("Second", "The Second")
    );
    for (page, fresh) in layout.pages().iter().zip(export_svg(layout.document())) {
        assert_eq!(*page.image, fresh);
    }
    let again = s.compile();
    assert_eq!(again.revision, good.revision);
    assert_eq!(again.pages_rendered, 0);
    assert!(s.layout(good.generation).is_none());
    assert!(s.layout(again.generation).is_some());
}

#[test]
fn repeated_images_move_but_each_click_uses_its_own_occurrence() {
    let text = "Same\n#pagebreak()\nSame";
    let mut s = session(text);
    assert_eq!(s.compile().pages_rendered, 1);
    let before = s.snapshot();
    let prefix = "New\n#pagebreak()\n";
    s.edit(MAIN, 0..0, prefix).unwrap();
    let report = s.compile();
    assert_eq!((report.pages, report.pages_rendered), (3, 1));
    let layout = current(&s);
    let pages = layout.pages();
    assert_ne!(pages[1], pages[2]);
    let cursor = layout.positions_for_cursor(MAIN, prefix.len() + 1)[0];
    for (index, offset) in [
        (1, prefix.len()),
        (2, prefix.len() + text.rfind("Same").unwrap()),
    ] {
        assert_eq!(pages[index].index, index);
        assert!(Arc::ptr_eq(
            &pages[index].image,
            &before.pages[index - 1].image
        ));
        let click = PagePoint {
            page: index,
            x: cursor.x + 0.5,
            y: cursor.y - 2.0,
        };
        assert!(
            matches!(layout.jump_from_click(click), Some(Jump::Source { offset: at, .. }) if at == offset)
        );
    }
    s.set_file(MAIN, "#oops").unwrap();
    assert_eq!(s.compile().errors, 1);
    assert!(s.snapshot().is_stale());
    s.set_file(MAIN, text).unwrap();
    assert_eq!(s.compile().pages_rendered, 0);
    assert_eq!(current(&s).pages().len(), 2);
    assert!(matches!(
        click_at(current(&s), MAIN, 1),
        Jump::Source { offset: 0, .. }
    ));
}

#[test]
fn identical_images_across_roots_do_not_reuse_spans_or_keep_obsolete_images() {
    let mut s = session("Word");
    s.set_file("other.typ", "// comment\nWord").unwrap();
    let first = s.compile();
    let original = Arc::downgrade(&s.snapshot().pages[0].image);
    s.set_main("other.typ").unwrap();
    assert_eq!(s.compile().pages_rendered, 0);
    assert!(s.layout(first.generation).is_none());
    assert!(original.upgrade().is_some());
    let Jump::Source { source, offset } = click_run(current(&s), "Word") else {
        panic!("no source for the new root")
    };
    assert_eq!(source.id().vpath().get_without_slash(), "other.typ");
    assert_eq!(offset, "// comment\n".len());
    s.set_file("other.typ", "Changed").unwrap();
    assert_eq!(s.compile().pages_rendered, 1);
    assert!(original.upgrade().is_none());
}

#[test]
fn cache_tracks_render_options_bleed_and_page_fill() {
    let text = "#set page(width: 100pt, height: 80pt, bleed: 5pt, margin: 10pt)\nWord";
    let mut s = session(text);
    s.compile();
    let first = s.snapshot();
    let at = text.find("Word").unwrap();
    let start = current(&s).positions_for_cursor(MAIN, at)[0];
    s.set_svg_options(SvgOptions {
        render_bleed: true,
        pretty: false,
    });
    assert!(s.snapshot().is_stale());
    assert_eq!(s.compile().pages_rendered, 1);
    let bleed = s.snapshot();
    assert_eq!(bleed.pages[0].image.width_pt, 110.0);
    assert_eq!(bleed.pages[0].image.height_pt, 90.0);
    assert_ne!(bleed.pages[0].image.svg, first.pages[0].image.svg);
    let layout = current(&s);
    assert_eq!(layout.positions_for_cursor(MAIN, at)[0].x, start.x + 5.0);
    assert!(matches!(click_at(layout, MAIN, at), Jump::Source { offset, .. } if offset == at));
    s.set_svg_options(SvgOptions {
        render_bleed: true,
        pretty: true,
    });
    assert_eq!(s.compile().pages_rendered, 1);
    assert_ne!(s.snapshot().pages[0].image.svg, bleed.pages[0].image.svg);
    s.set_file(MAIN, text.replace("width:", "fill: red, width:"))
        .unwrap();
    assert_eq!(s.compile().pages_rendered, 1);
    assert_eq!(s.compile().pages_rendered, 0);
}

#[test]
fn incremental_spans_in_main_and_includes_resolve_after_an_edit() {
    let text = "First paragraph.\n\nSecond paragraph.\n\nThird paragraph.\n\nLast paragraph.";
    for path in [MAIN, "chapter.typ"] {
        let mut s = session(text);
        if path != MAIN {
            s.set_file(MAIN, "#include \"chapter.typ\"").unwrap();
            s.set_file(path, text).unwrap();
        }
        let first = s.compile();
        let old = current(&s).source(path).unwrap();
        let at = text.find("Second").unwrap() + "Second".len();
        s.edit(path, at..at, " *bold*").unwrap();
        let next = s.compile();
        assert!(s.layout(first.generation).is_none());
        let layout = s.layout(next.generation).unwrap();
        let Jump::Source { source, offset } = click_at(layout, path, 45) else {
            panic!()
        };
        assert_eq!(source.id(), old.id());
        assert_eq!(source.id().vpath().get_without_slash(), path);
        assert_eq!(old.text(), text);
        assert_eq!(source.text(), text.replace("Second", "Second *bold*"));
        assert_eq!(offset, 44);
        assert!(source.text()[offset..].starts_with("Third"));
        assert!(std::ptr::eq(
            source.root(),
            layout.source(path).unwrap().root()
        ));
    }
}

#[test]
fn unicode_edits_and_rejected_mutations_keep_byte_offsets_consistent() {
    let mut s = session("héllo");
    s.set_file("data", [0xff]).unwrap();
    s.set_file("/chapter.typ", "étoile").unwrap();
    s.set_main("chapter.typ").unwrap();
    s.remove_file(MAIN).unwrap();
    let report = s.compile();
    assert!(s.edit("chapter.typ", 1..1, "!").is_err());
    assert!(s.edit("chapter.typ", 0..80, "!").is_err());
    assert!(s.edit(MAIN, 0..0, "!").is_err());
    assert!(s.edit("data", 0..0, "!").is_err());
    assert!(s.set_main("../escape").is_err());
    assert!(s.remove_file("chapter.typ").is_err());
    assert!(!s.remove_file("absent").unwrap());
    assert_eq!(s.snapshot().revision, report.revision);
    let layout = s.layout(report.generation).unwrap();
    assert!(layout.positions_for_cursor("chapter.typ", 1).is_empty());
    let start = layout.positions_for_cursor("chapter.typ", 2)[0];
    let click = PagePoint {
        x: start.x + 4.0,
        y: start.y - 2.0,
        ..start
    };
    assert!(matches!(
        layout.jump_from_click(click),
        Some(Jump::Source { offset: 2, .. })
    ));
    s.edit("chapter.typ", 0..2, "É").unwrap();
    assert_eq!(s.text("chapter.typ"), Some("Étoile"));
}

// Locate the first glyph of a run independently of source spans.
fn find(frame: &Frame, origin: Point, needle: &str) -> Option<Point> {
    frame.items().find_map(|(pos, item)| {
        let pos = origin + *pos;
        match item {
            FrameItem::Group(group) => find(&group.frame, pos, needle),
            FrameItem::Text(text) if text.text.starts_with(needle) => {
                Some(Point::new(pos.x + Abs::pt(0.5), pos.y - Abs::pt(2.0)))
            }
            _ => None,
        }
    })
}

fn click_run(layout: Layout<'_>, needle: &str) -> Jump {
    let p = find(&layout.document().pages()[0].frame, Point::zero(), needle).unwrap();
    layout
        .jump_from_click(PagePoint {
            page: 0,
            x: p.x.to_pt(),
            y: p.y.to_pt(),
        })
        .unwrap()
}

#[test]
fn generated_runs_external_links_and_internal_destinations() {
    let mut s = session(
        r#"#box(fill: yellow)[#text(weight: "bold", sys.inputs.name)]

#("Direct " + sys.inputs.name)

#link("https://example.org")[Outside]

#link(<target>)[Inside]
#pagebreak()
= Destination <target>"#,
    );
    assert_eq!(s.compile().errors, 0);
    let layout = current(&s);
    let generated = click_run(layout, "Ada");
    assert!(
        matches!(&generated, Jump::Text(text) if text == "Ada"),
        "{generated:?}"
    );
    assert!(matches!(click_run(layout, "Direct"), Jump::Source { .. }));
    assert!(matches!(click_run(layout, "Outside"), Jump::Url(url) if url == "https://example.org"));
    assert!(matches!(
        click_run(layout, "Inside"),
        Jump::Page(PagePoint { page: 1, .. })
    ));
    assert!(
        layout
            .jump_from_click(PagePoint {
                page: usize::MAX,
                x: 0.,
                y: 0.
            })
            .is_none()
    );
}

#[test]
fn generated_text_respects_foreground_shapes_and_images() {
    let text = r#"#place(top + left, text(weight: "bold", sys.inputs.name))"#;
    for (foreground, target) in [
        ("rect(width: 60pt, height: 30pt, fill: red)", Some("rect")),
        ("rect(width: 60pt, height: 30pt, stroke: 0.1pt)", None),
        (
            r#"image(bytes("<svg xmlns='http://www.w3.org/2000/svg' width='60' height='30'><rect width='60' height='30'/></svg>"), format: "svg")"#,
            Some("image"),
        ),
    ] {
        let doc = format!("{text}\n#place(top + left, {foreground})");
        let mut s = session(&doc);
        assert_eq!(s.compile().errors, 0, "{:?}", s.snapshot().diagnostics);
        let jump = click_run(current(&s), "Ada");
        match (target, &jump) {
            (Some(name), Jump::Source { offset, .. }) => {
                assert_eq!(*offset, doc.find(name).unwrap())
            }
            (None, Jump::Text(value)) => assert_eq!(value, "Ada"),
            _ => panic!("{foreground}: {jump:?}"),
        }
    }
}

#[test]
fn same_size_package_changes_invalidate_layout_and_report_exact_misses() {
    let spec = "@preview/greet:0.1.0".parse().unwrap();
    let mut s = session(
        "#import \"@preview/greet:0.1.0\": greet\n\
        #assert.eq(datetime.today(), datetime(year: 2026, month: 12, day: 6))\n\
        #set text(font: \"Libertinus Serif\")\n#greet(sys.inputs.name)",
    );
    for _ in 0..2 {
        assert_eq!(s.compile().errors, 1);
        let failed = s.snapshot();
        assert!(!failed.is_stale() && failed.pages.is_empty());
        assert_eq!(&*failed.missing_packages, std::slice::from_ref(&spec));
    }
    for word in ["Hello", "Hallo"] {
        let package = PackageBundle::builder(spec.clone())
            .file(
                "typst.toml",
                "[package]\nname = \"greet\"\nversion = \"0.1.0\"\nentrypoint = \"lib.typ\"\n",
            )
            .file("lib.typ", format!("#let greet(name) = [{word}, #name!]"))
            .build()
            .unwrap();
        let before = s.snapshot();
        s.replace_package_overrides(PackageBundleSet::from_bundles([package]).unwrap());
        if let Some(generation) = before.layout_generation {
            assert!(s.layout(generation).is_none());
        }
        let report = s.compile();
        assert_eq!(
            (report.errors, report.warnings, report.pages_rendered),
            (0, 0, 1)
        );
        assert!(s.snapshot().missing_packages.is_empty());
        let Jump::Source { source, .. } = click_run(current(&s), word) else {
            panic!()
        };
        assert!(source.text().contains(word));
        assert_eq!(source.id().vpath().get_without_slash(), "lib.typ");
    }
    let env = s
        .world()
        .environment()
        .to_builder()
        .input("name", "Bo")
        .build()
        .unwrap();
    s.replace_environment(env);
    assert!(s.snapshot().is_stale());
    assert_eq!(s.compile().pages_rendered, 1);
}

#[test]
fn glyph_warnings_survive_reuse_and_compiler_errors_keep_warnings() {
    let mut s = session(
        "// 🧊\n#let unused = \"🎲\"\n#hide[🪩]\n\
        #box[#emoji.phone #emoji.email #emoji.globe.meridian] 📱\u{fe0f}\u{200d}\n\
        #pagebreak()\nSecond page 📱",
    );
    for count in [2, 0] {
        let report = s.compile();
        assert_eq!((report.pages_rendered, report.warnings), (count, 3));
        assert_eq!(&*s.snapshot().missing_glyphs, &['📱', '📧', '🌐']);
    }
    s.replace_project(Project::from_source(
        "#set text(font: \"no-such-font-family\")\né🙂 #oops",
    ))
    .unwrap();
    let report = s.compile();
    assert_eq!((report.errors, report.warnings), (1, 1));
    let state = s.snapshot();
    assert!(state.is_stale() && state.missing_glyphs.is_empty());
    assert_eq!(state.diagnostics[0].byte_range(), Some(47..51));
    assert_eq!(
        state.diagnostics[1].missing_font(),
        Some("no-such-font-family")
    );
}
