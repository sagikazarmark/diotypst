use typst::layout::{Frame, FrameItem};
use typst::syntax::{FileId, RootedPath, SyntaxKind, VirtualPath, VirtualRoot};
use typst::{Feature, World};
use typst_embed::{
    FontSet, PackageBundle, PackageBundleSet, Project, ProjectValidationError, ProjectWorld,
    RenderDate, RenderDiagnostic, RenderEnvironment, compile_paged,
};

fn project_id(path: &str) -> FileId {
    RootedPath::new(VirtualRoot::Project, VirtualPath::new(path).unwrap()).intern()
}

fn environment() -> RenderEnvironment {
    RenderEnvironment::builder()
        .font_set(FontSet::from_font_files(typst_assets::fonts()))
        .render_date(RenderDate::from_ymd(2026, 12, 6).unwrap())
        .input("name", "Ada")
        .build()
        .unwrap()
}

fn frame_text(frame: &Frame) -> String {
    let mut result = String::new();
    for (_, item) in frame.items() {
        match item {
            FrameItem::Group(group) => result.push_str(&frame_text(&group.frame)),
            FrameItem::Text(text) => result.push_str(&text.text),
            _ => {}
        }
    }
    result
}

// Spans are generation-specific. Compare visible output and located diagnostics,
// not the internal span numbers embedded in the frames.
fn check(world: &ProjectWorld, expected: Option<&str>) -> Vec<RenderDiagnostic> {
    let mut fresh = world
        .environment()
        .world_builder(world.project().clone())
        .features(world.library().features.clone())
        .build()
        .unwrap();
    fresh.replace_package_overrides(world.package_overrides().clone());
    match (compile_paged(world), compile_paged(&fresh)) {
        (Ok(current), Ok(reference)) => {
            assert_eq!(current.warnings, reference.warnings);
            let pages = current.document.pages();
            assert_eq!(pages.len(), 1);
            assert_eq!(reference.document.pages().len(), 1);
            let frame = &pages[0].frame;
            let other = &reference.document.pages()[0].frame;
            assert_eq!(frame.size(), other.size());
            assert_eq!(frame_text(frame), frame_text(other));
            assert_eq!(frame_text(frame), expected.unwrap());
            #[cfg(feature = "svg")]
            assert_eq!(
                typst_embed::export_svg(&current.document),
                typst_embed::export_svg(&reference.document)
            );
            current.warnings
        }
        (Err(current), Err(reference)) => {
            assert_eq!(current, reference);
            assert!(expected.is_none(), "{current:?}");
            current
        }
        results => panic!("incremental and fresh results differ: {results:?}"),
    }
}

#[test]
fn edits_refresh_sources_and_binary_files_without_copying_other_files() {
    let project = Project::from_source("#include \"part.typ\";#read(\"data.txt\")");
    let mut world = environment().world(project).unwrap();
    check(&world, None);
    world.set_file("/parts/../part.typ", "First").unwrap();
    world.set_file("data.txt", b"one").unwrap();
    check(&world, Some("Firstone"));
    let snapshot = world.project().clone();
    let data = snapshot.file_bytes("data.txt").unwrap();
    assert_eq!(
        world.file(project_id("data.txt")).unwrap().as_ptr(),
        data.as_ptr()
    );

    world.set_file("/part.typ", "Other").unwrap();
    assert_eq!(world.project().files().len(), 3);
    assert_eq!(snapshot.file_bytes("part.typ").unwrap(), b"First");
    world.set_file("data.txt", "two").unwrap();
    check(&world, Some("Othertwo"));
    assert!(world.remove_file("/part.typ").unwrap());
    assert!(!world.remove_file("part.typ").unwrap());
    assert!(world.file(project_id("part.typ")).is_err());
    check(&world, None);
    world.set_file("part.typ", "Again").unwrap();
    check(&world, Some("Againtwo"));
    world.set_main("/part.typ").unwrap();
    assert_eq!(world.main(), project_id("part.typ"));
    world.remove_file("main.typ").unwrap();
    check(&world, Some("Again"));
    world.replace_project(snapshot).unwrap();
    check(&world, Some("Firstone"));
}

#[test]
fn rejected_changes_leave_the_project_and_entrypoint_intact() {
    let original = Project::from_source("Original");
    let mut world = environment().world(original.clone()).unwrap();
    for path in ["../escape.typ", "/", "a/../", ""] {
        assert!(world.set_file(path, "Invalid").is_err());
        assert!(world.remove_file(path).is_err());
        assert!(world.set_main(path).is_err());
    }
    assert!(matches!(
        world.set_main("absent.typ"),
        Err(ProjectValidationError::MissingRoot { .. })
    ));
    assert!(matches!(
        world.remove_file("/main.typ"),
        Err(ProjectValidationError::CannotRemoveRoot { .. })
    ));
    assert_eq!(world.main(), project_id("main.typ"));
    assert_eq!(world.project(), &original);
    check(&world, Some("Original"));
}

#[test]
fn incremental_spans_survive_batched_changes_and_inactive_files() {
    let text = "First paragraph.\n\nSecond paragraph.\n\nThird paragraph.\n\nLast paragraph.";
    let mut world = environment().world(Project::from_source(text)).unwrap();
    let main = world.main();
    let before = world.source(main).unwrap();
    let third = before
        .root()
        .children()
        .find(|node| node.kind() == SyntaxKind::Text && node.leaf_text().starts_with("Third"))
        .unwrap()
        .span();
    let edited = text.replace("Second", "Second *bold*");
    world.set_file("main.typ", edited.as_str()).unwrap();
    let current = world.source(main).unwrap();
    let offset = edited.find("Third").unwrap();
    assert_eq!(current.find(third).unwrap().offset(), offset);
    assert_eq!(before.text(), text);

    world.set_file("other.typ", "Other").unwrap();
    world.set_main("other.typ").unwrap();
    world.replace_environment(environment());
    check(&world, Some("Other"));
    let mut project = world.project().clone();
    project.set_main("main.typ").unwrap();
    project.remove_file("other.typ").unwrap();
    project.set_file("asset", vec![0xff]).unwrap();
    world.replace_project(project).unwrap();
    world.remove_file("asset").unwrap();
    let compiled = compile_paged(&world).unwrap();
    assert_eq!(compiled.document.pages().len(), 1);
    let after = world.source(main).unwrap();
    assert_eq!(after.find(third).unwrap().offset(), offset);
    assert!(std::ptr::eq(after.root(), current.root()));

    #[cfg(feature = "ide")]
    {
        use typst_embed::IdeWorld;
        use typst_ide::{Jump, jump_from_click, jump_from_cursor};
        assert_eq!(world.files(), [main]);
        let position = jump_from_cursor(&compiled.document, &after, offset + 1)[0];
        assert_eq!(
            jump_from_click(&world, &compiled.document, &position),
            Some(Jump::File(main, offset))
        );
    }
}

const SPEC: &str = "@preview/greet:0.1.0";
const SOURCE: &str = "#import \"@preview/greet:0.1.0\": greet\n\
    #assert.eq(datetime.today(), datetime(year: 2026, month: 12, day: 6))\n\
    #set text(font: \"Libertinus Serif\")\n\
    #greet(sys.inputs.name)";

fn greet(word: &str) -> PackageBundle {
    PackageBundle::builder(SPEC.parse().unwrap())
        .file(
            "typst.toml",
            "[package]\nname = \"greet\"\nversion = \"0.1.0\"\nentrypoint = \"lib.typ\"\n",
        )
        .file("lib.typ", format!("#let greet(name) = [{word}, #name!]\n"))
        .build()
        .unwrap()
}

#[test]
fn environment_updates_match_fresh_compilation_including_cached_misses() {
    let mut world = environment().world(Project::from_source(SOURCE)).unwrap();
    let spec: typst_embed::PackageSpec = SPEC.parse().unwrap();
    for _ in 0..2 {
        check(&world, None);
        assert_eq!(world.take_missing_packages(), std::slice::from_ref(&spec));
        assert!(world.take_missing_packages().is_empty());
    }
    let base = world
        .environment()
        .to_builder()
        .package_bundle(greet("Hello"))
        .build()
        .unwrap();
    world.replace_environment(base.clone());
    assert!(check(&world, Some("Hello, Ada!")).is_empty());
    assert!(world.take_missing_packages().is_empty());
    let builder = base.to_builder().replace_package_bundle(greet("Hallo"));
    world.replace_environment(builder.clone().build().unwrap());
    check(&world, Some("Hallo, Ada!"));
    world.replace_environment(builder.clone().input("name", "Bo").build().unwrap());
    check(&world, Some("Hallo, Bo!"));
    world.replace_environment(
        builder
            .clone()
            .render_date(RenderDate::default())
            .build()
            .unwrap(),
    );
    check(&world, None);
    let mono = typst_assets::fonts()
        .find(|bytes| {
            typst::text::FontInfo::iter(bytes).any(|info| info.family == "DejaVu Sans Mono")
        })
        .unwrap();
    world.replace_environment(
        builder
            .clone()
            .font_set(FontSet::from_font_files([mono]))
            .build()
            .unwrap(),
    );
    let warnings = check(&world, Some("Hallo, Ada!"));
    assert!(
        warnings
            .iter()
            .any(|d| d.missing_font() == Some("libertinus serif"))
    );
    world.replace_environment(
        builder
            .replace_package_bundle(greet("é🙂 #oops"))
            .build()
            .unwrap(),
    );
    let errors = check(&world, None);
    assert_eq!(errors[0].source_identity().unwrap().package(), Some(SPEC));
    world.replace_environment(base);
    assert!(check(&world, Some("Hello, Ada!")).is_empty());
    world.replace_environment(environment());
    check(&world, None);
    assert_eq!(world.take_missing_packages(), [spec]);
}

#[test]
fn overrides_shadow_entire_bundles_and_survive_environment_replacement() {
    let base = environment()
        .to_builder()
        .package_bundle(greet("Hello"))
        .build()
        .unwrap();
    let mut world = ProjectWorld::for_html(Project::from_source(SOURCE), base.clone()).unwrap();
    let overrides = |bundle| PackageBundleSet::from_bundles([bundle]).unwrap();
    world.replace_package_overrides(overrides(greet("Local")));
    world.replace_environment(base.to_builder().input("name", "Bo").build().unwrap());
    assert!(world.library().features.is_enabled(Feature::Html));
    check(&world, Some("Local, Bo!"));
    let incomplete = PackageBundle::builder(SPEC.parse().unwrap())
        .file("other.typ", "")
        .build()
        .unwrap();
    world.replace_package_overrides(overrides(incomplete));
    check(&world, None);
    assert!(world.take_missing_packages().is_empty());
    world.replace_package_overrides(PackageBundleSet::new());
    check(&world, Some("Hello, Bo!"));
}
