{
  lib,
  pkgs,
  crane,
  rustToolchainFor,
  profile ? "release",
  dontStrip ? false,
  extraEnv ? { },
}:
let
  craneLib = crane.overrideToolchain rustToolchainFor;
  rustToolchain = rustToolchainFor pkgs;
  root = ../.;
  src = lib.fileset.toSource {
    inherit root;
    fileset = lib.fileset.unions [
      (craneLib.fileset.commonCargoSources root)
    ];
  };

  commonArgs = {
    inherit src;
    strictDeps = true;
    buildInputs = [ ];
    nativeBuildInputs = [ ];

    env = {
      CARGO_PROFILE = profile;
    }
    // extraEnv;
  };

  cargoArtifacts = craneLib.buildDepsOnly commonArgs;

  mainProgram = (craneLib.crateNameFromCargoToml { inherit src; }).pname;
in
craneLib.buildPackage (
  commonArgs
  // {
    inherit cargoArtifacts dontStrip;

    # Tests run explicitly via `checks.test`, not on every package build.
    doCheck = false;

    passthru = {
      inherit
        cargoArtifacts
        commonArgs
        craneLib
        rustToolchain
        ;
    };

    meta = { inherit mainProgram; };
  }
)
