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
      ../crates/carabiner-migrator/tests
      ../crates/carabiner-job-queue/migrations
      ../crates/carabiner-activitystreams/README.md
      ../crates/carabiner-webfinger/README.md
    ];
  };

  pname = "carabiner";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;
  commonArgs = {
    inherit src pname version;
    cargoExtraArgs = "--locked --workspace";
    strictDeps = true;
    buildInputs = [ ];
    nativeBuildInputs = [ ];

    env = {
      CARGO_PROFILE = profile;
    }
    // extraEnv;
  };

  cargoArtifacts = craneLib.buildDepsOnly commonArgs;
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
  }
)
