set ignore-comments := true

# The typst-assets tag the demo's browser fonts come from.
typst_assets_version := "0.15.0"

# List the recipes.
[private]
default:
    @just --list --unsorted

# Run the CI jobs (the demo's included; deploying it is not).
ci: fmt clippy test package doc demo-test demo-build demo-build-fullstack

# Check formatting.
fmt:
    cargo fmt --all --check

# Run clippy.
clippy:
    cargo clippy --workspace --all-targets --all-features --locked -- --deny warnings

# Run the native test suite.
test:
    cargo test --workspace --all-features --locked

# `cargo publish` without uploading, as the Release workflow packages: catches files missing from
# a package and dev-dependencies that `cargo publish` strips.
[doc("Build the published crates from their packaged sources.")]
package:
    cargo publish --dry-run --workspace --locked

# Build the documentation, denying rustdoc warnings.
[env("RUSTDOCFLAGS", "--deny warnings")]
doc:
    cargo doc --workspace --all-features --no-deps --locked

# Audit Cargo.lock for vulnerable crates.
audit:
    cargo audit

# Build the demo's stylesheet (Tailwind CSS and daisyUI) into demo/build.
[working-directory("demo")]
demo-css:
    npm ci
    npm run build

# Fetch Typst's standard fonts, which the browser demo loads, into demo/public/fonts. Rerun it
# after a Typst upgrade (bump `typst_assets_version` first).
[doc("Fetch the demo's browser fonts from typst-assets.")]
[working-directory("demo")]
demo-fonts:
    #!/usr/bin/env bash
    set -euo pipefail

    fonts=(
        LibertinusSerif-Regular.otf
        LibertinusSerif-Bold.otf
        LibertinusSerif-Italic.otf
        LibertinusSerif-BoldItalic.otf
        LibertinusSerif-Semibold.otf
        LibertinusSerif-SemiboldItalic.otf
        NewCMMath-Bold.otf
        NewCMMath-Book.otf
        NewCMMath-Regular.otf
        NewCM10-Regular.otf
        NewCM10-Bold.otf
        NewCM10-Italic.otf
        NewCM10-BoldItalic.otf
        DejaVuSansMono-Bold.ttf
        DejaVuSansMono-BoldOblique.ttf
        DejaVuSansMono-Oblique.ttf
        DejaVuSansMono.ttf
    )

    prefix="typst-assets-{{ typst_assets_version }}/files/fonts"

    rm -rf public/fonts
    mkdir -p public/fonts
    curl --fail --silent --show-error --location \
        "https://github.com/typst/typst-assets/archive/refs/tags/v{{ typst_assets_version }}.tar.gz" \
        | tar -xz -C public/fonts --strip-components=3 "${fonts[@]/#/$prefix/}"

# The generated assets the demo builds embed.
[private]
demo-assets: demo-css demo-fonts

# Run the demo's native tests: the shared package allowlist, and the server's support helpers.
[working-directory("demo")]
demo-test: demo-css
    cargo test --locked
    cargo test --locked --features server

# Build the demo the way it deploys into demo/dist: the web SPA (dist/public, the Worker's static
# assets) and the Cloudflare Worker (dist/worker, the package proxy).
[doc("Build the demo's Cloudflare Worker bundle.")]
[working-directory("demo")]
demo-build: demo-assets
    rm -rf dist
    dx bundle --release --platform web --fullstack false --debug-symbols false --out-dir dist
    worker-build --release --out-dir dist/worker . --no-default-features --features worker

# Build the native fullstack demo (the server flavor, with the Server Render Route) into
# demo/target/fullstack. It does not deploy anywhere: this checks that it builds.
[doc("Build the native fullstack demo.")]
[working-directory("demo")]
demo-build-fullstack: demo-assets
    dx bundle --release --fullstack true --debug-symbols false --out-dir target/fullstack

# Deploy the built demo (`just demo-build`) to Cloudflare, with CLOUDFLARE_ACCOUNT_ID and
# CLOUDFLARE_API_TOKEN from the environment.
[doc("Deploy the built demo to production.")]
[working-directory("demo")]
demo-deploy:
    wrangler deploy

# Upload the built demo (`just demo-build`) as a preview version under the `pr-<number>` alias,
# without deploying it, and print wrangler's version-upload entry (JSON, with `preview_url` and
# `preview_alias_url`). Needs the same environment as `demo-deploy`.
[doc("Upload the built demo as a pull request preview.")]
[working-directory("demo")]
demo-preview pull_request commit:
    #!/usr/bin/env bash
    set -euo pipefail

    tag="$(cut -c1-7 <<<"{{ commit }}")"
    output="$(mktemp)"
    trap 'rm -f "$output"' EXIT

    WRANGLER_OUTPUT_FILE_PATH="$output" wrangler versions upload \
        --tag "$tag" \
        --message "Preview for PR #{{ pull_request }} ($tag)" \
        --preview-alias "pr-{{ pull_request }}" >&2

    jq --compact-output --exit-status 'select(.type == "version-upload")' "$output"
