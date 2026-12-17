//! Write a PDF and an SVG from the same one-page layout.

use std::{env, fs, path::PathBuf};
use typst_embed::{PdfOptions, Project, RenderEnvironment, compile_paged, export_pdf, export_svg};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let output = env::args_os()
        .nth(1)
        .map(PathBuf::from)
        .ok_or("expected an output directory")?;
    let project =
        Project::from_source("#set page(width: 100pt, height: 50pt, margin: 0pt)\nScaled page.");
    let world = RenderEnvironment::default().world(project)?;
    let compiled = compile_paged(&world).expect("valid example document");
    let pdf = export_pdf(&world, &compiled.document, &PdfOptions::default())?;
    let pages = export_svg(&compiled.document);

    fs::create_dir_all(&output)?;
    fs::write(output.join("scaled.pdf"), pdf.bytes())?;
    fs::write(output.join("scaled.svg"), &pages[0].svg)?;
    Ok(())
}
