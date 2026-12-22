{ inputs, ... }:
{
  perSystem =
    { config, ... }:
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

        # The sandbox has no PostgreSQL server. CI runs those tests in a separate job.
        test = craneLib.cargoTest (
          checkArgs
          // {
            cargoTestExtraArgs = "-- --skip on_postgres";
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
