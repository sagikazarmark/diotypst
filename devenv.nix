{ pkgs, ... }:

{
  # Required by arborium
  env.CC_wasm32_unknown_unknown = "${pkgs.llvmPackages.clang-unwrapped}/bin/clang";

  packages = with pkgs; [
    just
    jq

    lld

    # The `system-downloader` feature links OpenSSL (`just clippy`, `just test`).
    pkg-config
    openssl

    cargo-audit
    cargo-deny
    cargo-dist
    cargo-release
    cargo-watch
  ];

  # `dx`, wasm-bindgen and wasm-opt at the versions demo/Cargo.lock pins
  # (`just demo-build`, `just demo-build-fullstack`).
  dioxus = {
    enable = true;

    cargoLock = ./demo/Cargo.lock;
  };

  # Builds the demo's Cloudflare Worker (`just demo-build`), at the version
  # demo/Cargo.lock pins.
  worker-build = {
    enable = true;

    cargoLock = ./demo/Cargo.lock;
  };

  # Deploys the demo (`just demo-deploy`, `just demo-preview`).
  wrangler.enable = true;

  languages = {
    rust = {
      enable = true;
      channel = "stable";
      targets = [ "wasm32-unknown-unknown" ];
    };

    javascript = {
      enable = true;

      npm.enable = true;
    };
  };
}
