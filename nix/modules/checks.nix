{ inputs, ... }:
{
  perSystem =
    { config, pkgs, ... }:
    let
      package = config.packages.debug;
      inherit (package.passthru) commonArgs cargoArtifacts craneLib;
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
              pkgs.cacert
              pkgs.postgresql_19
              pkgs.postgresqlTestHook
              pkgs.versitygw
            ];
            postgresqlTestUserOptions = "LOGIN CREATEDB";
            postgresqlTestSetupPost = ''
              export POSTGRES_DATABASE_URL="postgresql://$PGUSER@/$PGDATABASE?host=$PGHOST"
            '';
          }
        );

        audit = craneLib.cargoAudit {
          inherit (commonArgs) src pname version;
          advisory-db = inputs.advisory-db;
        };

        deny = craneLib.cargoDeny {
          inherit (commonArgs) src pname version;
        };
      };
    };
}
