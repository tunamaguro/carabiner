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
      # Migrations and queries are embedded into the binary at compile time.
      (lib.fileset.fileFilter (file: file.hasExt "sql") ../crates)
    ];
  };

  # The root Cargo.toml is a virtual workspace, so name the package explicitly.
  pname = "carabiner";
  version = (lib.importTOML ../Cargo.toml).workspace.package.version;

  commonArgs = {
    inherit src pname version;
    strictDeps = true;
    buildInputs = [ ];
    nativeBuildInputs = [ ];

    env = {
      CARGO_PROFILE = profile;
    }
    // extraEnv;
  };

  cargoArtifacts = craneLib.buildDepsOnly commonArgs;

  mainProgram = "carabiner";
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
