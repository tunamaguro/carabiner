{
  inputs,
  extraComponents ? [
    "rustfmt"
    "clippy"
    "rust-analyzer"
    "rust-src"
  ],
  extraTargets ? [ ],
  ...
}:
pkgs:
let
  rustToolchainFor =
    p:
    let
      toolchain =
        (inputs.rust-overlay.lib.mkRustBin { } p).fromRustupToolchainFile
          ../rust-toolchain.toml;

    in
    toolchain.override (old: {
      extensions = pkgs.lib.unique (old.extensions ++ extraComponents);
      targets = pkgs.lib.unique (old.targets ++ extraTargets);
    });
in
pkgs.callPackage ./build.nix {
  crane = inputs.crane.mkLib pkgs;
  inherit rustToolchainFor;
}
