# typst-package-source

[![crates.io](https://img.shields.io/crates/v/typst-package-source?style=flat-square)](https://crates.io/crates/typst-package-source)
[![docs.rs](https://img.shields.io/docsrs/typst-package-source?style=flat-square)](https://docs.rs/typst-package-source)

**Explicit, policy-gated Typst package resolution: the Package Source seam, in-memory
bundles, registries, and archives.**

Packages resolve ahead of rendering, never implicitly mid-compile, through the async
`PackageSource` trait (with `Send` futures on native targets and non-`Send` futures on
wasm) or its synchronous sibling `SyncPackageSource`. Sources compose in ordered chains,
and any source can be gated by a serializable `PackagePolicy` allowlist/denylist.

The base build depends only on `typst-syntax`, so package tooling, including registries,
proxies, vendoring, CI, and serverless workers, compiles without the Typst compiler or any render
backend, including on wasm.

## Install

```toml
[dependencies]
typst-package-source = "0.3"
```

## Quick Start

An explicit in-memory Package Bundle, gated by an allowlist, resolved through the
Package Source seam:

```rust
use typst_package_source::{
    GatedPackages, MemoryPackages, PackageBundle, PackagePolicy, SyncPackageSource,
};

let bundle = PackageBundle::builder("@preview/example:1.0.0".parse().expect("spec should parse"))
    .file("typst.toml", "[package]\nname = \"example\"\nversion = \"1.0.0\"\nentrypoint = \"lib.typ\"\n")
    .file("lib.typ", "#let answer = 42")
    .build()
    .expect("package bundle should be valid");
let source = GatedPackages::new(
    MemoryPackages::new([bundle]).expect("package source should be valid"),
    PackagePolicy::deny_all().allow("@preview/example".parse().expect("pattern should parse")),
);

let resolved = source.resolve_sync(&"@preview/example:1.0.0".parse().expect("spec should parse"))
    .expect("allowed package should resolve");
```

## Feature Flags

- `serde`: serializable Package Policies and Bundles.
- `archive` (wasm-safe): parse verbatim Typst Universe `.tar.gz` archives into Package
  Bundles.
- `inspect`: adds `typst.toml` inspection to `archive`.
- `zip`: adds stored and deflated ZIP input to `inspect`.
- `browser` (wasm32): adds `FetchPackageSource` and enables `archive`. No Dioxus,
  compiler or native downloader is needed.
- `fs-packages` (native): serve unpacked packages from Typst CLI-style package
  directories.
- `download` (native): download packages from a Typst Universe-style registry.
- `system-downloader` (native): the built-in native HTTPS downloader from typst-kit.
  Uses the operating system's TLS stack, which links OpenSSL on Linux.
- `rustls-downloader` (native): the same job with rustls, so the build links no OpenSSL
  and no system TLS library, and needs no pkg-config or libssl-dev. Trust roots still
  come from the platform certificate store. rustls's `ring` backend still compiles a
  small amount of C and assembly through `cc`, so a C compiler is still required. Pick
  one downloader or the other; enabling `system-downloader` anywhere in the build brings
  OpenSSL back through Cargo feature unification.
- `vendor` (native): pre-download verbatim package archives for embedding.

## Sources

- `MemoryPackages`: explicit in-memory `PackageBundle`s.
- `PackageBundle::from_tar_gz` (feature `archive`, wasm-safe): parse verbatim Typst
  Universe `.tar.gz` archives, typically embedded with `include_bytes!`.
- `FsPackages` (feature `fs-packages`, implemented directly on the typst-kit type):
  unpacked packages from a Typst CLI-style package directory.
- `SystemPackages` (feature `fs-packages`, typst-kit): the full Typst CLI resolution
  chain as one source: data directory, cache directory, Universe download.
- `RegistryPackages` (feature `download`): verbatim archive downloads from Typst Universe
  or a mirror through a typst-kit `Downloader`, with an optional `FsPackages` cache and
  typst-cli-style `VersionNotFound` diagnostics from the package index.
- `vendor_package_archives` (feature `vendor`): pre-download verbatim archives for
  embedding or serving.

### Local packages and Universe

On native targets, `SyncPackageSourceChain::universe(downloader)` (`download`) checks
the system data directory for all namespaces, then the CLI cache and registry for
`@preview` only. Unlike `SystemPackages::new`, it can download without a cache.
It implements both source traits. Supply the application's own downloader, for
example `RustlsDownloader::new("my-app/1.0")` with `rustls-downloader`. Gate the
whole chain with `GatedPackages` to check policy before any lookup.

On wasm32, use `typst-package-source` directly with `features = ["browser"]`:

```rust
use typst_package_source::{FetchPackageSource, PackagePolicy, PackageSource};

let source = FetchPackageSource::proxy().with_policy(
    PackagePolicy::deny_all().allow("@preview/example".parse().expect("valid pattern")),
);
let spec = "@preview/example:1.0.0".parse().expect("valid spec");
let bundle = source.resolve(&spec).await?;
```

`proxy()` uses `/typst/packages`; the server enforces its own policy.
`universe()` uses `https://packages.typst.org` and `with_base_url` accepts
a mirror. Direct requests require CORS. Denied specs make no request.
The browser cancels downloads that exceed the default archive limit (512 MiB),
even when the response omits `Content-Length`.

## Inspect an upload

With `inspect`, read files first, then choose the namespace using the declared
name and version. The host decides file types, policies and user-facing messages.

```rust
use typst_package_source::{PackageArchive, PackageArchiveError, PackageBundle};

fn upload(bytes: &[u8], namespace: &str) -> Result<PackageBundle, PackageArchiveError> {
    let archive = PackageArchive::from_tar_gz(bytes, Default::default())?;
    let package = archive.inspect()?;
    let info = &package.manifest().package;
    println!("{}:{} ({})", info.name, info.version, info.entrypoint);
    package.into_bundle(namespace)
}
```

For ZIP use `PackageArchive::from_zip` (`zip`). To ignore Finder metadata,
call `archive.retain_files(|p| !p.starts_with("__MACOSX/") && !p.ends_with(".DS_Store"))`
on the mutable archive before inspection. All entries count against the limits.
`inspect()` accepts a root manifest or removes one enclosing folder shared by
every file. It checks UTF-8, TOML (at most 1 MiB), package name, version and
entrypoint existence using Typst path resolution. `into_bundle("local")` on
the inspected package validates the exact spec and compiler requirement.

For registry archives, `PackageBundle::from_tar_gz(spec, bytes)` still keeps
all regular files in archive order, including any enclosing folder, without
requiring a manifest. `PackageArchive::from_tar_gz(bytes, limits)` exposes the
same tree via `files()` and accepts custom `PackageArchiveLimits`; call
`into_bundle(spec)` directly to skip inspection.

**Reader limits and compatibility:** both formats default to 512 MiB input,
100,000 records, 256 MiB per file and 256 MiB total expanded data. Limit
incoming bytes before buffering them too. ZIP indexes the bounded input before
checking member count. Tar counts directories and extension records including
their payloads, limits extensions to 64 KiB, and bounds the inflated stream.
GNU long names precede local PAX paths; a PAX size must agree with the header.
Links and special entries previously skipped by the tar reader now fail.
Both readers reject ambiguous trees, absolute paths, drive prefixes, backslashes,
`..` components and paths longer than 4096 bytes. Tar names must be UTF-8 on
every platform. `./` is accepted; normalized duplicates are rejected.

## Proxy Core

`ProxyArchiveRequest` is the transport-free core of a package proxy: archive-name parsing
through Typst's own spec validation, Package Policy enforcement, upstream URL
construction, and the response header constants. Adapters do the IO: an axum router
(see `diotypst`) or a fetch-based serverless handler build on the same core.

## Related Crates

This crate is the package-acquisition tier of the
[diotypst](https://github.com/sagikazarmark/diotypst) workspace:
`typst-package-source` (typst-syntax tier) → `typst-embed` (worlds and rendering) →
`diotypst` (Dioxus integration). Both higher-level crates re-export this crate.
Enable `browser`, `inspect` or `zip` directly on `typst-package-source` for
standalone acquisition or upload handling.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sagikazarmark/diotypst/blob/main/LICENSE-APACHE) or <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](https://github.com/sagikazarmark/diotypst/blob/main/LICENSE-MIT) or <http://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.
