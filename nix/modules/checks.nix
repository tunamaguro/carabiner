{ inputs, ... }:
{
  perSystem =
    { config, pkgs, ... }:
    let
      package = config.packages.debug;
      inherit (package.passthru) commonArgs cargoArtifacts craneLib;
      src = commonArgs.src;
      checkArgs = commonArgs // {
        inherit cargoArtifacts;
      };
    in
    {
      checks = {
        build = config.packages.default;

        clippy = craneLib.cargoClippy (
          checkArgs
          // {
            cargoClippyExtraArgs = "--all-targets -- --deny warnings";
          }
        );

        test = craneLib.cargoTest (
          checkArgs
          // {
            nativeCheckInputs = [
              pkgs.postgresql_19
              pkgs.postgresqlTestHook
            ];
            postgresqlTestUserOptions = "LOGIN CREATEDB";
            postgresqlTestSetupPost = ''
              export CARABINER_TEST_POSTGRES="host=$PGHOST user=$PGUSER dbname=$PGDATABASE"
            '';
          }
        );

        audit = craneLib.cargoAudit {
          inherit src;
          advisory-db = inputs.advisory-db;
        };

        deny = craneLib.cargoDeny {
          inherit src;
        };
      };
    };
}
