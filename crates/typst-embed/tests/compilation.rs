use typst_embed::*;

fn world(source: &str) -> ProjectWorld {
    RenderEnvironment::builder()
        .font_set(FontSet::from_font_files(typst_assets::fonts()))
        .build()
        .unwrap()
        .world(Project::from_source(source))
        .unwrap()
}

#[test]
fn one_layout_serves_each_enabled_paged_exporter() {
    let world = world(
        "#set page(width: 120pt, height: 72pt, margin: 8pt)\nFirst\n\
         #set page(width: 96pt, height: 60pt, margin: 8pt)\nSecond",
    );
    let Compilation { document, warnings } = compile_paged(&world).unwrap();
    assert!(warnings.is_empty(), "{warnings:?}");
    assert_eq!(document.pages().len(), 2);

    #[cfg(feature = "pdf")]
    {
        let pdf = export_pdf(&world, &document, &PdfOptions::default()).unwrap();
        assert!(pdf.bytes().starts_with(b"%PDF-"));
    }

    #[cfg(feature = "page-images")]
    {
        let images = export_page_images(&document, PageImageOptions::new(1.5)).unwrap();
        assert_eq!(images.page_count(), 2);
        for (page, size) in images.pages().iter().zip([(180, 108), (144, 90)]) {
            assert!(page.bytes().starts_with(b"\x89PNG"));
            assert_eq!((page.width(), page.height()), size);
        }
    }

    #[cfg(feature = "svg")]
    {
        let pages = export_svg(&document);
        assert_eq!(pages.len(), 2);
        for (page, size) in pages.iter().zip([(120.0, 72.0), (96.0, 60.0)]) {
            assert!(page.svg.starts_with("<svg"));
            assert_eq!((page.width_pt, page.height_pt), size);
        }
    }
}

#[test]
fn fallback_is_a_warning_and_does_not_hide_unrelated_errors() {
    let fallback = world("#set text(font: \"Missing Family\")\nHello");
    let compiled = compile_paged(&fallback).unwrap();
    let warning = compiled
        .warnings
        .iter()
        .find(|d| d.missing_font().is_some())
        .unwrap();
    assert_eq!(warning.severity(), DiagnosticSeverity::Warning);
    assert_eq!(warning.missing_font(), Some("missing family"));
    assert_eq!(compiled.document.pages().len(), 1);

    let broken = world("#set text(font: \"no-such-font-family\")\né🙂 #oops");
    let diagnostics = compile_paged(&broken).unwrap_err();
    let warning = diagnostics
        .iter()
        .find(|d| d.missing_font() == Some("no-such-font-family"))
        .unwrap();
    assert_eq!(warning.byte_range(), Some(16..37));
    let range = warning.source_range().unwrap();
    assert_eq!((range.start_line(), range.start_column()), (0, 16));

    let error = &diagnostics[0];
    assert_eq!(error.severity(), DiagnosticSeverity::Error);
    assert!(error.message().contains("oops"));
    assert_eq!(error.byte_range(), Some(47..51));
    assert_eq!(
        error.project_path().unwrap().get_without_slash(),
        "main.typ"
    );
    let range = error.source_range().unwrap();
    assert_eq!((range.start_line(), range.start_column()), (1, 4));
    assert_eq!((range.end_line(), range.end_column()), (1, 8));

    #[cfg(feature = "pdf")]
    {
        assert!(export_pdf(&fallback, &compiled.document, &PdfOptions::default()).is_ok());
        assert_eq!(
            render_pdf_world(&fallback),
            Err(RenderError::Diagnostics(compiled.warnings))
        );
        assert_eq!(
            render_pdf_world(&broken),
            Err(RenderError::Diagnostics(diagnostics))
        );
    }
}

#[test]
fn bom_counts_for_file_bytes_but_not_source_columns() {
    use typst::{World, diag::SourceDiagnostic, syntax::DiagSpan};

    let world = world("\u{feff}#oops");
    let errors = compile_paged(&world).unwrap_err();
    let raw = SourceDiagnostic::warning(DiagSpan::from_range(world.main(), 4..8), "raw");
    let external = to_render_diagnostics(&world, [raw]);
    for diagnostic in [&errors[0], &external[0]] {
        assert_eq!(diagnostic.byte_range(), Some(4..8));
        let range = diagnostic.source_range().unwrap();
        assert_eq!((range.start_column(), range.end_column()), (1, 5));
    }
}

#[test]
fn package_errors_use_package_relative_bytes_and_unicode_columns() {
    let bundle = PackageBundle::builder("@preview/example:1.2.3".parse().unwrap())
        .file(
            "typst.toml",
            "[package]\nname = \"example\"\nversion = \"1.2.3\"\nentrypoint = \"lib.typ\"\n",
        )
        .file("lib.typ", "é🙂 #oops")
        .build()
        .unwrap();
    let world = RenderEnvironment::builder()
        .package_bundle(bundle)
        .build()
        .unwrap()
        .world(Project::from_source("#import \"@preview/example:1.2.3\""))
        .unwrap();
    let diagnostics = compile_paged(&world).unwrap_err();
    let error = diagnostics
        .iter()
        .find(|d| d.message().contains("oops"))
        .unwrap();
    assert!(error.project_path().is_none());
    let id = error.source_identity().unwrap();
    assert_eq!(id.package(), Some("@preview/example:1.2.3"));
    assert_eq!(id.path(), "lib.typ");
    assert_eq!(error.byte_range(), Some(8..12));
    let range = error.source_range().unwrap();
    assert_eq!((range.start_line(), range.start_column()), (0, 4));
    assert_eq!((range.end_line(), range.end_column()), (0, 8));
}

#[test]
fn public_conversion_preserves_hints_and_detached_messages() {
    use typst::diag::SourceDiagnostic;
    use typst::syntax::Span;

    let overlay = WorldOverlay::new(world("Hello"));
    let message = SourceDiagnostic::warning(Span::detached(), "warning")
        .with_hint("first")
        .with_hint("second");
    let diagnostics = to_render_diagnostics(&overlay, [message]);
    let warning = &diagnostics[0];
    assert_eq!(warning.hints(), ["first", "second"]);
    assert!(warning.source_identity().is_none());
    assert!(warning.byte_range().is_none());
    assert!(warning.source_range().is_none());
}

#[cfg(feature = "pdf")]
#[test]
fn pdf_options_reach_the_exporter() {
    let world = world("Hello");
    let compiled = compile_paged(&world).unwrap();
    let options = PdfOptions {
        page_ranges: Some(typst::layout::PageRanges::new(vec![])),
        tagged: true,
        ..PdfOptions::default()
    };
    let RenderError::Diagnostics(errors) =
        export_pdf(&world, &compiled.document, &options).unwrap_err()
    else {
        panic!("tagged PDF cannot restrict the page range");
    };
    assert!(errors[0].message().contains("tagged PDF"));
    assert_eq!(errors[0].severity(), DiagnosticSeverity::Error);
}

#[cfg(feature = "html")]
#[test]
fn html_has_its_own_target_and_locates_export_errors() {
    let project = Project::from_source(r#"#context if target() == "html" [Semantic] else [Paged]"#);
    let environment = RenderEnvironment::default();
    assert!(compile_html(&environment.world(project.clone()).unwrap()).is_err());
    let mut world = ProjectWorld::for_html(project, environment).unwrap();
    let compiled = compile_html(&world).unwrap();
    let html = export_html(&world, &compiled.document).unwrap();
    assert!(html.as_str().contains("Semantic"));
    assert_eq!(html, render_html_world(&world).unwrap());

    world
        .replace_project(Project::from_source(
            "é🙂\n#html.elem(\"script\")[</script>]",
        ))
        .unwrap();
    let compiled = compile_html(&world).unwrap();
    let RenderError::Diagnostics(mut errors) = export_html(&world, &compiled.document).unwrap_err()
    else {
        panic!("expected HTML export diagnostics");
    };
    assert!(errors[0].message().contains("closing tag"));
    assert_eq!(errors[0].source_identity().unwrap().path(), "main.typ");
    assert_eq!(errors[0].source_range().unwrap().start_line(), 1);
    assert!(errors[0].byte_range().unwrap().start >= "é🙂\n".len());
    assert!(!compiled.warnings.is_empty());
    errors.extend(compiled.warnings);
    assert_eq!(
        render_html_world(&world),
        Err(RenderError::Diagnostics(errors))
    );
}
