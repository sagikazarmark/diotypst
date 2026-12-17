#![cfg(feature = "archive")]

use std::io::Write;
use typst_package_source::{
    PackageArchive, PackageArchiveError as Error, PackageArchiveLimits as Limits, PackageBundle,
};

// Raw records allow names and extension combinations that a normal writer
// refuses or silently normalizes. Same cases as the typst-pack reader.
type Record<'a> = (&'a [u8], u8, &'a [u8]);
const FILE: Record = (b"./lib.typ", b'0', b"hello");

fn tar(records: &[Record]) -> Vec<u8> {
    let mut raw = Vec::new();
    for &(path, kind, body) in records {
        let mut header = tar::Header::new_gnu();
        header.as_old_mut().name[..path.len()].copy_from_slice(path);
        header.set_entry_type(tar::EntryType::new(kind));
        header.set_size(body.len() as u64);
        header.set_cksum();
        raw.extend(header.as_bytes());
        raw.extend(body);
        raw.resize(raw.len().next_multiple_of(512), 0);
    }
    raw.extend([0; 1024]);
    gzip(&raw)
}

fn gzip(raw: &[u8]) -> Vec<u8> {
    let mut writer = flate2::write::GzEncoder::new(Vec::new(), Default::default());
    writer.write_all(raw).unwrap();
    writer.finish().unwrap()
}

fn expand(records: &[Record]) -> Result<PackageArchive, Error> {
    PackageArchive::from_tar_gz(&tar(records), Limits::default())
}

#[test]
fn reject_ambiguous_names_links_and_truncated_files() {
    for name in [
        b"../lib.typ".as_slice(),
        b"a/../lib.typ",
        b"a\\..\\lib.typ",
        b"/lib.typ",
        b"./C:/lib.typ",
        b"\xff.typ",
    ] {
        assert!(expand(&[(name, b'0', b"")]).is_err(), "{name:?}");
    }
    // Hard link, symbolic link, FIFO and GNU long link.
    for &kind in b"126K" {
        assert!(expand(&[FILE, (b"other", kind, b"")]).is_err());
    }
    assert!(matches!(
        expand(&[FILE, (b"lib.typ", b'0', b"")]),
        Err(Error::DuplicatePath { .. })
    ));
    assert!(
        expand(&[
            (b"lib.typ/nested", b'0', b""),
            (b"lib.typ.bak", b'0', b""),
            FILE
        ])
        .is_err()
    );

    let mut header = tar::Header::new_gnu();
    header.set_path("lib.typ").unwrap();
    header.set_size(5);
    header.set_cksum();
    let mut raw = header.as_bytes().to_vec();
    raw.push(42);
    assert!(PackageArchive::from_tar_gz(&gzip(&raw), Limits::default()).is_err());
    raw[0] ^= 1;
    raw.resize(2048, 0);
    assert!(PackageArchive::from_tar_gz(&gzip(&raw), Limits::default()).is_err());
}

#[test]
fn extensions_are_bounded_and_apply_to_the_next_member_only() {
    let gnu: Record = (b"././@LongLink", b'L', b"prefer.typ\0");
    let pax: Record = (b"pax", b'x', b"10 path=z\n");
    let global: Record = (b"pax", b'g', b"15 comment=git\n");
    let archive = expand(&[global, gnu, pax, FILE, pax, FILE, FILE]).unwrap();
    assert_eq!(
        archive.files().map(|(p, _)| p).collect::<Vec<_>>(),
        ["prefer.typ", "z", "lib.typ"]
    );
    for extension in [pax, gnu] {
        assert!(expand(&[extension]).is_err());
        assert!(expand(&[extension, extension, FILE]).is_err());
    }
    assert!(expand(&[(b"pax", b'x', b"9 size=6\n"), FILE]).is_err());
    assert!(expand(&[(b"pax", b'x', b"9 size=5\n"), FILE]).is_ok());
    for (kind, max) in [(b'L', 4096), (b'g', 65536)] {
        let name = vec![b'a'; max + 1];
        assert!(expand(&[(b"ext", kind, &name[..max]), FILE]).is_ok());
        assert!(matches!(
            expand(&[(b"ext", kind, &name), FILE]),
            Err(Error::Limit { .. })
        ));
    }
}

fn check_limits(
    bytes: &[u8],
    total: u64,
    read: fn(&[u8], Limits) -> Result<PackageArchive, Error>,
) {
    let exact = Limits {
        max_archive_bytes: bytes.len() as u64,
        max_entries: 2,
        max_file_bytes: 5,
        max_total_bytes: total,
    };
    read(bytes, exact).unwrap();
    for limit in [
        Limits {
            max_archive_bytes: exact.max_archive_bytes - 1,
            ..exact
        },
        Limits {
            max_entries: 1,
            ..exact
        },
        Limits {
            max_file_bytes: 4,
            ..exact
        },
        Limits {
            max_total_bytes: total - 1,
            ..exact
        },
    ] {
        assert!(
            matches!(read(bytes, limit), Err(Error::Limit { .. })),
            "{limit:?}"
        );
    }
}

#[test]
fn directories_and_metadata_consume_the_same_budget_as_files() {
    for record in [
        (b"dir".as_slice(), b'5', b"x".as_slice()),
        (b"a", b'0', b"abc"),
        (b"long", b'L', b"new.typ\0"),
        (b"pax", b'x', b"10 path=z\n"),
        (b"global", b'g', b"15 comment=git\n"),
    ] {
        check_limits(
            &tar(&[record, FILE]),
            5 + record.2.len() as u64,
            PackageArchive::from_tar_gz,
        );
    }
}

#[test]
fn registry_adapter_keeps_the_folder_and_does_not_require_a_manifest() {
    let bytes = tar(&[(b"wrapper/data", b'0', b"\0\xff")]);
    let bundle =
        PackageBundle::from_tar_gz("@preview/example:1.0.0".parse().unwrap(), bytes).unwrap();
    assert_eq!(bundle.file_bytes("wrapper/data").unwrap(), b"\0\xff");
}

#[cfg(feature = "inspect")]
const MANIFEST: &str = "[package]\nname='greet'\nversion='0.1.0'\nentrypoint='./lib.typ'\n";

#[cfg(feature = "inspect")]
#[test]
fn inspect_then_choose_a_namespace() {
    for prefix in ["", "greet/"] {
        let archive = expand(&[
            (
                format!("{prefix}typst.toml").as_bytes(),
                b'0',
                MANIFEST.as_bytes(),
            ),
            (format!("{prefix}lib.typ").as_bytes(), b'0', b"hello"),
            (format!("{prefix}assets/data").as_bytes(), b'0', b"\xff"),
        ])
        .unwrap();
        let package = archive.inspect().unwrap();
        let info = &package.manifest().package;
        assert_eq!(info.name, "greet");
        assert_eq!(info.version.to_string(), "0.1.0");
        let bundle = package.into_bundle("preview").unwrap();
        assert_eq!(bundle.spec().to_string(), "@preview/greet:0.1.0");
        assert_eq!(bundle.file_bytes("assets/data").unwrap(), b"\xff");
    }
}

#[cfg(feature = "inspect")]
#[test]
fn reject_ambiguous_roots_invalid_manifests_and_missing_entrypoints() {
    for (path, entry) in [
        (b"sub/typst.toml".as_slice(), FILE),
        (b"deep/sub/typst.toml", (b"deep/sub/lib.typ", b'0', b"")),
    ] {
        assert!(matches!(
            expand(&[(path, b'0', MANIFEST.as_bytes()), entry])
                .unwrap()
                .inspect(),
            Err(Error::MissingManifest)
        ));
    }
    let inspect = |data: &[u8]| {
        expand(&[(b"typst.toml", b'0', data), FILE])
            .unwrap()
            .inspect()
    };
    assert!(matches!(
        inspect(&vec![b' '; (1 << 20) + 1]),
        Err(Error::Limit { .. })
    ));
    for data in [
        b"\xff".as_slice(),
        b"bad",
        MANIFEST.replace("greet", "bad name").as_bytes(),
    ] {
        assert!(matches!(inspect(data), Err(Error::InvalidManifest { .. })));
    }
    for path in ["missing.typ", "../lib.typ"] {
        assert!(matches!(
            inspect(MANIFEST.replace("./lib.typ", path).as_bytes()),
            Err(Error::MissingEntrypoint { .. })
        ));
    }
    assert!(matches!(
        inspect(MANIFEST.as_bytes()).unwrap().into_bundle("a/b"),
        Err(Error::InvalidNamespace { .. })
    ));
    let future = format!("{MANIFEST}compiler='99.0.0'\n");
    let error = inspect(future.as_bytes())
        .unwrap()
        .into_bundle("local")
        .unwrap_err();
    assert!(error.to_string().contains("requires Typst 99.0.0"));
}

#[cfg(feature = "zip")]
mod zipped {
    use super::*;
    use std::io::Cursor;
    use zip::write::SimpleFileOptions;

    fn zip(files: &[(&str, &[u8])]) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for &(name, content) in files {
            writer
                .start_file(name, SimpleFileOptions::default())
                .unwrap();
            writer.write_all(content).unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn host_can_ignore_finder_metadata_before_inspection() {
        let bytes = zip(&[
            ("greet/typst.toml", MANIFEST.as_bytes()),
            ("greet/lib.typ", b"hello"),
            ("__MACOSX/greet/._lib.typ", b"metadata"),
        ]);
        let mut archive = PackageArchive::from_zip(&bytes, Limits::default()).unwrap();
        archive.retain_files(|p| !p.starts_with("__MACOSX/"));
        let bundle = archive.inspect().unwrap().into_bundle("local").unwrap();
        assert_eq!(bundle.spec().to_string(), "@local/greet:0.1.0");
        assert_eq!(bundle.file_bytes("lib.typ").unwrap(), b"hello");
    }

    #[test]
    fn zip_expansion_checks_actual_bytes_against_both_headers() {
        let mut bytes = zip(&[("a.typ", &[0; 65536])]);
        let central = bytes.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
        // Make both headers agree on a tiny size for the deflated data.
        for offset in [22, central + 24] {
            bytes[offset..offset + 4].copy_from_slice(&1u32.to_le_bytes());
        }
        let limits = Limits {
            max_total_bytes: 1,
            ..Limits::default()
        };
        assert!(PackageArchive::from_zip(&bytes, limits).is_err());
    }

    #[test]
    fn zip_checks_sizes_paths_raw_duplicates_and_links() {
        let mut bytes = zip(&[("a.typ", b"hello"), ("b.typ", b"abc")]);
        check_limits(&bytes, 8, PackageArchive::from_zip);
        for i in 0..bytes.len() - 4 {
            if &bytes[i..i + 5] == b"b.typ" {
                bytes[i] = b'a';
            }
        }
        let read = |bytes: &[u8]| PackageArchive::from_zip(bytes, Limits::default());
        assert!(read(&bytes).is_err());
        assert!(read(&zip(&[("lib.typ", b"a"), ("./lib.typ", b"b")])).is_err());
        assert!(read(&zip(&[("a/../lib.typ", b"a")])).is_err());
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .add_symlink("link", "lib.typ", SimpleFileOptions::default())
            .unwrap();
        assert!(read(&writer.finish().unwrap().into_inner()).is_err());
    }
}
