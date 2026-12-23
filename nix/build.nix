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
      # Migrations are embedded at compile time.
      (lib.fileset.fileFilter (file: file.hasExt "sql") ../crates)
      # Also holds a non-SQL file that the macro test expects it to skip.
      ../crates/carabiner-migrate/tests/migrations
    ];
  };

  # The root Cargo.toml is a virtual workspace, so name the package explicitly.
  pname = "carabiner";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  commonArgs = {
    inherit src pname version;
    # Driver code sits behind cargo features, so build, lint, and test every one.
    cargoExtraArgs = "--locked --workspace --all-features";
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
